//! Linear's API over the host's `http` grant. The plugin holds the user's
//! personal API key (kept by the host's `secrets`) and never runs a local
//! program. Reads, and the writes the panels make after a confirmation.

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
        Target::Issue { identifier, .. } => {
            (graphql::ISSUE, json!({ "identifier": identifier }), "issue")
        }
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

pub fn sign_out() -> Result<(), Failure> {
    secrets::secret_delete(TOKEN_SECRET).map_err(host_failure)
}

/// The name of the user a key belongs to, which proves Linear accepts it.
pub fn viewer(token: &str) -> Result<String, Failure> {
    let data = graphql::run_with(token, graphql::VIEWER, json!({}))?;
    match data.pointer("/viewer/name").and_then(Value::as_str) {
        Some(name) if !name.trim().is_empty() => Ok(name.trim().to_string()),
        // A user without a name still proves the key works.
        _ if data.pointer("/viewer/id").is_some_and(Value::is_string) => Ok(String::new()),
        _ => Err(Failure::NotSignedIn),
    }
}

/// One issue in full, by identifier (`ENG-123`).
pub fn load_issue(identifier: &str) -> Result<Value, Failure> {
    let data = graphql::run(graphql::ISSUE_FULL, json!({ "identifier": identifier }))?;
    match data.get("issue") {
        Some(issue) if issue.is_object() => Ok(issue.clone()),
        _ => Err(Failure::NotFound),
    }
}

/// The teams the key can see, as `(id, label)`, at most 50.
pub fn teams() -> Result<Vec<(String, String)>, Failure> {
    let data = graphql::run(graphql::TEAMS, json!({}))?;
    let nodes = data
        .pointer("/teams/nodes")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    Ok(nodes
        .iter()
        .filter_map(|team| {
            let id = team.get("id")?.as_str()?;
            let name = team.get("name").and_then(Value::as_str).unwrap_or_default();
            let key = team.get("key").and_then(Value::as_str).unwrap_or_default();
            let label = if name.is_empty() { key } else { name };
            Some((id.to_string(), label.to_string()))
        })
        .take(50)
        .collect())
}

/// Runs a mutation and gives back its payload when Linear says `success`.
fn mutate(query: &str, variables: Value, field: &str) -> Result<Value, Failure> {
    let data = graphql::run(query, variables)?;
    match data.get(field) {
        Some(payload) if payload.get("success").and_then(Value::as_bool) == Some(true) => {
            Ok(payload.clone())
        }
        _ => Err(Failure::Status(0)),
    }
}

pub fn comment_create(issue_id: &str, body: &str) -> Result<(), Failure> {
    mutate(
        graphql::COMMENT_CREATE,
        json!({ "input": { "issueId": issue_id, "body": body } }),
        "commentCreate",
    )
    .map(drop)
}

pub fn set_state(issue_id: &str, state_id: &str) -> Result<(), Failure> {
    mutate(
        graphql::ISSUE_UPDATE,
        json!({ "id": issue_id, "input": { "stateId": state_id } }),
        "issueUpdate",
    )
    .map(drop)
}

/// `None` removes the assignee.
pub fn set_assignee(issue_id: &str, user_id: Option<&str>) -> Result<(), Failure> {
    mutate(
        graphql::ISSUE_UPDATE,
        json!({ "id": issue_id, "input": { "assigneeId": user_id } }),
        "issueUpdate",
    )
    .map(drop)
}

/// A new issue's identifier and link.
pub struct Created {
    pub identifier: String,
    pub url: String,
}

pub fn create_issue(team_id: &str, title: &str, description: &str) -> Result<Created, Failure> {
    let payload = mutate(
        graphql::ISSUE_CREATE,
        json!({ "input": { "teamId": team_id, "title": title, "description": description } }),
        "issueCreate",
    )?;
    let text = |key: &str| {
        payload
            .pointer(&format!("/issue/{key}"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    Ok(Created {
        identifier: text("identifier"),
        url: text("url"),
    })
}
