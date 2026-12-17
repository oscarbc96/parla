//! App slash commands: the list (`commands.list`) and running one
//! (`chat.command`), as the web client does (2026-12-15 capture,
//! fixtures/app-commands).

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::client::Retry;
use crate::{ApiError, Priority, WebClient, method};

/// One command an app answers, from `commands.list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppCommandRaw {
    /// Without the slash.
    pub name: String,
    pub desc: String,
    pub usage: String,
    /// The app's id.
    pub app: String,
    pub app_name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Entry {
    #[serde(rename = "type")]
    kind: String,
    desc: String,
    usage: String,
    app: String,
    app_name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CommandsList {
    commands: BTreeMap<String, Entry>,
}

/// Why `chat.command` did not run an app command.
#[derive(Debug, PartialEq, thiserror::Error)]
pub enum AppCommandFailure {
    /// `dispatch_failed`: the app did not answer (about 3 s).
    #[error("the app did not answer")]
    NoAnswer,
    /// `restricted_in_threads`: sent with a `thread_ts` the command refuses.
    #[error("not available in threads")]
    NotInThreads,
    /// `unknown_command`.
    #[error("unknown command")]
    Unknown,
    #[error(transparent)]
    Api(ApiError),
}

/// `text` as the `blocks` JSON of one plain `rich_text` section (what
/// `chat.command` takes in place of `text`); no text element when it is empty.
pub fn plain_blocks(text: &str) -> String {
    let elements = if text.is_empty() {
        serde_json::json!([])
    } else {
        serde_json::json!([{ "type": "text", "text": text }])
    };
    serde_json::json!([{
        "type": "rich_text",
        "elements": [{ "type": "rich_text_section", "elements": elements }],
    }])
    .to_string()
}

impl From<ApiError> for AppCommandFailure {
    fn from(e: ApiError) -> Self {
        let known = match &e {
            ApiError::Slack { error, .. } => match error.as_str() {
                "dispatch_failed" => Some(Self::NoAnswer),
                "restricted_in_threads" => Some(Self::NotInThreads),
                "unknown_command" => Some(Self::Unknown),
                _ => None,
            },
            _ => None,
        };
        known.unwrap_or(Self::Api(e))
    }
}

impl WebClient {
    /// `commands.list`: only the commands of apps (`type` other than `core`),
    /// by name without the slash and lowercase.
    pub async fn commands_list(&self) -> Result<Vec<AppCommandRaw>, ApiError> {
        let r: CommandsList = self
            .call(method::COMMANDS_LIST, &[], Priority::Background)
            .await?;
        Ok(r.commands
            .into_iter()
            .filter(|(_, e)| e.kind != "core")
            .map(|(name, e)| AppCommandRaw {
                name: name.trim_start_matches('/').to_lowercase(),
                desc: e.desc,
                usage: e.usage,
                app: e.app,
                app_name: e.app_name,
            })
            .collect())
    }

    /// `chat.command` for an app command. `command` is the name without the
    /// slash, `text_blocks` the `rich_text` blocks JSON of what follows it (no
    /// `text` field is sent). No message comes back: the app's answer arrives
    /// on the socket. Never retried blindly, a repeat would run the app twice.
    #[allow(clippy::too_many_arguments)]
    pub async fn app_command(
        &self,
        channel: &str,
        team_id: &str,
        command: &str,
        app_id: &str,
        text_blocks: &str,
        thread_ts: Option<&str>,
        client_token: &str,
    ) -> Result<(), AppCommandFailure> {
        let slash = format!("/{}", command.trim_start_matches('/'));
        let mut params = vec![
            ("command", slash.as_str()),
            ("disp", slash.as_str()),
            ("blocks", text_blocks),
            ("channel", channel),
            ("client_token", client_token),
            ("team_id", team_id),
            ("app_id", app_id),
        ];
        if let Some(t) = thread_ts {
            params.push(("thread_ts", t));
        }
        params.push(("_x_reason", "executeCommand"));
        self.call_ok(method::CHAT_COMMAND, &params, Priority::User, Retry::Write)
            .await
            .map_err(AppCommandFailure::from)
    }
}
