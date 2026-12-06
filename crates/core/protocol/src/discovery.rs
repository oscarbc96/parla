//! Discovery (§3), tokens and scopes (§5), session and devices (§5.4).

use serde::{Deserialize, Serialize};

use crate::{Id, Micros, is_false};

pub const SCOPE_CHAT: &str = "chat";
pub const SCOPE_ADMIN: &str = "admin";
pub const SCOPE_READ: &str = "read";

/// Split a space separated `scope` string.
pub fn parse_scopes(scope: &str) -> Vec<&str> {
    scope.split_whitespace().collect()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Discovery {
    pub protocol: ProtocolVersions,
    pub server: ServerInfo,
    pub organisation: OrganisationInfo,
    pub api_url: String,
    pub events_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permalink: Option<String>,
    pub auth: AuthInfo,
    /// The browser client the server itself serves at `web_url`, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<WebInfo>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub extensions: Vec<ExtensionInfo>,
}

impl Discovery {
    pub fn has_capability(&self, name: &str) -> bool {
        self.capabilities.iter().any(|c| c == name)
    }

    /// The highest version both sides speak (§4).
    pub fn best_version(&self, supported: &[u32]) -> Option<u32> {
        self.protocol
            .versions
            .iter()
            .copied()
            .filter(|v| supported.contains(v))
            .max()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProtocolVersions {
    pub versions: Vec<u32>,
    pub preferred: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrganisationInfo {
    pub id: Id,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
}

/// The browser client a server serves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WebInfo {
    /// The bundle's version, when it states one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuthInfo {
    pub issuer: String,
    pub client_id: String,
    /// The public client of browsers (`parla-web`); same issuer, PKCE and
    /// redirect rules, web devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_client_id: Option<String>,
    /// Informational: `password`, `passkey`, `sso`, `token`, others.
    #[serde(default)]
    pub methods: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub dev_tokens: bool,
}

/// Server limits. Omitted values take the defaults of the document's example.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    pub message_bytes: u64,
    pub file_bytes: u64,
    pub files_per_message: u32,
    pub history_page: u32,
    pub event_log: u64,
    pub idempotency_s: u64,
    pub keepalive_s: u64,
    /// Distinct reactions (emoji) on one message.
    pub reactions_per_message: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            message_bytes: 40_000,
            file_bytes: 1_073_741_824,
            files_per_message: 10,
            history_page: 200,
            event_log: 100_000,
            idempotency_s: 604_800,
            keepalive_s: 60,
            reactions_per_message: 50,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExtensionInfo {
    pub name: String,
    #[serde(default)]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Token endpoint success body (§5.1).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    #[serde(default = "bearer")]
    pub token_type: String,
    #[serde(default)]
    pub expires_in: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<Id>,
}

fn bearer() -> String {
    "Bearer".into()
}

/// OAuth endpoint error body (RFC 6749); not the §6.4 body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OAuthError {
    pub error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_description: Option<String>,
}

/// `GET /v1/session` (§5.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub user: SessionUser,
    pub device_id: Id,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub workspaces: Vec<SessionWorkspace>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionUser {
    pub id: Id,
    pub handle: String,
    #[serde(default)]
    pub display_name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionWorkspace {
    pub id: Id,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(default = "member_role")]
    pub role: String,
}

fn member_role() -> String {
    "member".into()
}

/// One entry of `GET /v1/devices`. The document gives no shape; this is the
/// minimal useful one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: Id,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub created: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<Micros>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub current: bool,
    /// The device's call identity key (P§9.5.3), when it registered one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_identity: Option<String>,
}

/// `GET /v1/permalinks/{uuid}` (§3): where a message, a document or a list
/// is, for a viewer who can read it. `kind` is `message`, `document` or
/// `list`; a message has `conversation`, `ts` and maybe `thread_root`, a
/// document `document` and `title`, a list `list` and `title`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PermalinkTarget {
    #[serde(default = "message_kind")]
    pub kind: String,
    pub workspace: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

fn message_kind() -> String {
    "message".into()
}
