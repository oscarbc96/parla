//! Passkeys (§5) and export jobs (§11).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Id, Micros};

/// A passkey as listed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Passkey {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub created: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<Micros>,
    #[serde(default)]
    pub user_verified: bool,
}

/// `POST /me/passkeys/options`: the WebAuthn creation options.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PasskeyRegisterOptions {
    pub challenge: String,
    /// `PublicKeyCredentialCreationOptions` as JSON.
    pub public_key: Value,
}

/// `POST /me/passkeys`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegisterPasskey {
    pub id: String,
    pub client_data_json: String,
    pub attestation_object: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

/// `PATCH /me/passkeys/{id}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenamePasskey {
    pub name: String,
}

/// The options of a passkey sign-in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PasskeySigninOptions {
    pub challenge: String,
    pub rp_id: String,
    #[serde(default)]
    pub user_verification: String,
    #[serde(default)]
    pub timeout: u64,
    #[serde(default)]
    pub allow: Vec<Value>,
}

/// The assertion of a passkey sign-in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PasskeyAssertion {
    pub id: String,
    pub client_data_json: String,
    pub authenticator_data: String,
    pub signature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_handle: Option<String>,
}

/// `POST /me/passkeys/link`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PasskeyLink {
    pub url: String,
    pub expires_in_s: u64,
}

/// `POST /admin/exports` and `POST /me/export`. `since` is microseconds or an
/// RFC 3339 time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StartExport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<Value>,
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub no_files: bool,
}

/// The `202` answer of a start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportStarted {
    pub id: Id,
    pub state: String,
    pub scope: String,
}

/// An export job.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportJob {
    pub id: Id,
    /// `admin` or `member`.
    pub scope: String,
    /// `queued`, `running`, `done` or `failed`.
    pub state: String,
    #[serde(default)]
    pub created: Micros,
    #[serde(default)]
    pub finished: Option<Micros>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
    /// The schedule that made a recurring export (`null` for the others).
    #[serde(default)]
    pub schedule: Option<Id>,
}

/// `GET /admin/exports` and `GET /me/exports`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportList {
    #[serde(default)]
    pub exports: Vec<ExportJob>,
}

/// `POST .../exports/{id}/link`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportLink {
    pub url: String,
    pub expires_at: Micros,
    #[serde(default)]
    pub single_use: bool,
}
