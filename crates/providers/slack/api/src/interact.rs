//! Interactive content from apps: pressed block controls, dialogs (views) and
//! app shortcuts, as the web client calls them (2026-12-15 capture,
//! docs/providers/slack/web-client/interactivity.md).

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, value::RawValue};

use crate::client::Retry;
use crate::{ApiError, Priority, WebClient, method};

/// A control pressed in a message. The JSON strings are the control's own
/// element and its container as the message parser kept them.
#[derive(Debug, Clone, Copy)]
pub struct BlockAction<'a> {
    /// The app that sent the message.
    pub service_id: &'a str,
    pub service_team_id: &'a str,
    /// The element, verbatim.
    pub element: &'a str,
    pub block_id: &'a str,
    /// JSON of the chosen option (`{text, value}`).
    pub selected_option: Option<&'a str>,
    pub selected_date: Option<&'a str>,
    /// `{type[, attachment_id]}`; the message ids below are added to it.
    pub container: &'a str,
    pub channel_id: &'a str,
    pub message_ts: &'a str,
    pub is_ephemeral: bool,
    pub client_token: &'a str,
}

/// A button or menu of an old-style attachment, pressed. The call is read from
/// the official client's code, not captured.
#[derive(Debug, Clone, Copy)]
pub struct AttachmentAction<'a> {
    /// JSON: the pressed action and where it was pressed.
    pub payload: &'a str,
    /// The bot that sent the message.
    pub service_id: &'a str,
    pub app_id: Option<&'a str>,
    pub bot_user_id: Option<&'a str>,
    pub client_token: &'a str,
}

/// The answer to `views.submit`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ViewSubmitted {
    /// `clear`, `errors`, `update` or `push`; none: the dialog just closes.
    pub response_action: Option<String>,
    /// Message per block id.
    pub errors: BTreeMap<String, String>,
    pub view: Option<Box<RawValue>>,
}

/// One shortcut an app offers.
#[derive(Debug, Clone, Deserialize)]
pub struct AppActionRaw {
    pub action_id: String,
    #[serde(default)]
    pub callback_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub desc: String,
    /// `message_action` or `global_action`.
    #[serde(rename = "type", default)]
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AppActionsRaw {
    pub app_id: String,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub actions: Vec<AppActionRaw>,
}

#[derive(Deserialize)]
struct AppCommands {
    #[serde(default)]
    app_actions: Vec<AppActionsRaw>,
}

impl WebClient {
    /// A control pressed in a message (`blocks.actions`). The app answers on
    /// its own, so a success says only that it was told. Never repeated blindly.
    pub async fn block_actions(&self, a: &BlockAction<'_>) -> Result<(), ApiError> {
        let bad = |m: &str| ApiError::Config(format!("block action: {m}"));
        let mut element: Value = serde_json::from_str(a.element).map_err(|_| bad("element"))?;
        let el = element.as_object_mut().ok_or_else(|| bad("element"))?;
        el.insert("block_id".into(), a.block_id.into());
        if let Some(o) = a.selected_option {
            let o: Value = serde_json::from_str(o).map_err(|_| bad("option"))?;
            el.insert("selected_option".into(), o);
        }
        if let Some(d) = a.selected_date {
            el.insert("selected_date".into(), d.into());
        }
        let mut container: Value =
            serde_json::from_str(a.container).map_err(|_| bad("container"))?;
        let c = container.as_object_mut().ok_or_else(|| bad("container"))?;
        // The sender is named by `service_id`; the container does not carry it.
        c.remove("bot_id");
        c.remove("bot_team_id");
        c.insert("channel_id".into(), a.channel_id.into());
        c.insert("is_ephemeral".into(), a.is_ephemeral.into());
        c.insert("message_ts".into(), a.message_ts.into());
        let actions = Value::Array(vec![element]).to_string();
        let container = container.to_string();
        self.call_ok(
            method::BLOCKS_ACTIONS,
            &[
                ("service_id", a.service_id),
                ("service_team_id", a.service_team_id),
                ("client_token", a.client_token),
                ("actions", &actions),
                ("container", &container),
                ("state", r#"{"values":{}}"#),
                ("_x_reason", "dispatch_action_to_developer"),
            ],
            Priority::User,
            Retry::Write,
        )
        .await
    }

    /// A button or menu of an old-style attachment
    /// (`chat.attachmentAction`). Never repeated blindly.
    pub async fn attachment_action(&self, a: &AttachmentAction<'_>) -> Result<(), ApiError> {
        let mut params = vec![
            ("payload", a.payload),
            ("client_token", a.client_token),
            ("service_id", a.service_id),
        ];
        if let Some(id) = a.app_id {
            params.push(("app_id", id));
        }
        if let Some(id) = a.bot_user_id {
            params.push(("bot_user_id", id));
        }
        self.call_ok(
            method::ATTACHMENT_ACTION,
            &params,
            Priority::User,
            Retry::Write,
        )
        .await
    }

    /// Submits a dialog; `state` is `{"values":{block:{action:{type, ...}}}}`.
    pub async fn views_submit(
        &self,
        view_id: &str,
        state: &str,
        client_token: &str,
    ) -> Result<ViewSubmitted, ApiError> {
        self.call_write(
            method::VIEWS_SUBMIT,
            &[
                ("client_token", client_token),
                ("view_id", view_id),
                ("state", state),
                ("_x_reason", "submit-view"),
            ],
            Priority::User,
        )
        .await
    }

    /// The shortcuts the installed apps offer.
    pub async fn app_commands(&self) -> Result<Vec<AppActionsRaw>, ApiError> {
        let r: AppCommands = self
            .call(method::CLIENT_APP_COMMANDS, &[], Priority::Visible)
            .await?;
        Ok(r.app_actions)
    }

    /// Runs a shortcut. `context` is `{channel_id[, message_ts]}`; `team_id`
    /// goes with global shortcuts only. `reason` is the menu it came from
    /// (`message-shortcuts-menu`, `command-autocomplete-menu`). The app answers
    /// on its own: a refusal is `dispatch_failed`.
    pub async fn apps_actions_execute(
        &self,
        action_id: &str,
        app_id: &str,
        team_id: Option<&str>,
        context: &str,
        client_token: &str,
        reason: &str,
    ) -> Result<(), ApiError> {
        let mut params = vec![("action_id", action_id), ("app_id", app_id)];
        if let Some(t) = team_id {
            params.push(("team_id", t));
        }
        params.extend([
            ("context", context),
            ("client_token", client_token),
            ("_x_reason", reason),
        ]);
        self.call_ok(
            method::APPS_ACTIONS_EXECUTE,
            &params,
            Priority::User,
            Retry::Write,
        )
        .await
    }
}
