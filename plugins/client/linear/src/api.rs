//! Linear's API over the host's `http` grant. The plugin holds the user's
//! personal API key (kept by the host's `secrets`) and never runs a local
//! program. Reads only.

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::secrets;
use serde_json::{Value, json};

use crate::graphql;
use crate::target::Target;

const TOKEN_SECRET: &str = "api_key";

/// Why Linear gave nothing to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    NotSignedIn,
    /// No connection, or the host refused the request.
    Offline,
    /// Linear's rate limit, or the host's own request limit.
    TooMany,
    /// More data than the host passes on.
    TooLarge,
    NotFound,
    /// Any other HTTP status.
    Status(u16),
    /// Linear answered with a message.
    Refused(String),
}

/// The `Authorization` value for a key. A personal API key goes as is; an
/// OAuth token would add `Bearer ` here.
pub fn auth_header(token: &str) -> String {
    token.to_string()
}

/// The key saved by the user, or [`Failure::NotSignedIn`].
pub fn token() -> Result<String, Failure> {
    match secrets::secret_get(TOKEN_SECRET) {
        Ok(Some(token)) if !token.trim().is_empty() => Ok(token.trim().to_string()),
        Ok(_) => Err(Failure::NotSignedIn),
        Err(error) => Err(host_failure(error)),
    }
}

pub fn save_token(token: &str) -> Result<(), Failure> {
    secrets::secret_set(TOKEN_SECRET, token.trim()).map_err(host_failure)
}

/// The record a link points at, as Linear's JSON.
pub fn load(target: &Target) -> Result<Value, Failure> {
    let (query, variables, field) = match target {
        Target::Issue { identifier, .. } => (
            graphql::ISSUE,
            json!({ "identifier": identifier }),
            "issue",
        ),
        Target::Project { slug_id, .. } => {
            (graphql::PROJECT, json!({ "slugId": slug_id }), "project")
        }
        Target::Cycle {
            team_key, number, ..
        } => (
            graphql::CYCLE,
            json!({ "key": team_key, "number": number }),
            "cycles",
        ),
    };
    let data = graphql::run(query, variables)?;
    let found = match target {
        Target::Cycle { .. } => data
            .get(field)
            .and_then(|cycles| cycles.get("nodes"))
            .and_then(|nodes| nodes.get(0)),
        _ => data.get(field),
    };
    match found {
        Some(record) if record.is_object() => Ok(record.clone()),
        _ => Err(Failure::NotFound),
    }
}

pub(crate) fn host_failure(error: Error) -> Failure {
    match error {
        Error::Offline | Error::Failed(_) | Error::Denied(_) => Failure::Offline,
        Error::Limit(what) => {
            let what = what.to_lowercase();
            if ["stdout", "output", "size", "bytes", "body"]
                .iter()
                .any(|word| what.contains(word))
            {
                Failure::TooLarge
            } else {
                Failure::TooMany
            }
        }
        _ => Failure::Status(0),
    }
}
