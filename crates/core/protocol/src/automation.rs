//! Automation (§9.9): bots, slash commands, subscriptions, interactive
//! messages and automatic replies.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Content, Id, Micros};

/// A bot (§9.9.1). It is also a member with `is_bot`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bot {
    pub id: Id,
    pub handle: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub owner: Id,
    #[serde(default)]
    pub created: Micros,
    #[serde(default)]
    pub deactivated: bool,
}

/// `POST /bots`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateBot {
    pub handle: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_file: Option<Id>,
}

/// `PATCH /bots/{id}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchBot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::nullable"
    )]
    pub avatar_file: Option<Option<Id>>,
    /// Scopes to keep: every token of the bot loses the others at once.
    /// Adding a scope is `400` (capability `named_scopes`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<String>>,
}

/// `POST /bots/{id}/tokens` and `/me/tokens`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateToken {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_s: Option<u64>,
}

/// A personal access token as listed; `token` appears only when it is issued
/// or rotated (§5.5.1).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccessToken {
    pub id: Id,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub created: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<Micros>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// A slash command as listed (§9.9.2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub usage: String,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<Micros>,
}

/// `POST /commands`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RegisterCommand {
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<Id>,
}

/// `POST /commands/{name}/invoke`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct InvokeCommand {
    pub conversation: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<Micros>,
    #[serde(default)]
    pub text: String,
}

/// The `200` answer of a built-in command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandOk {
    pub ok: bool,
    /// Text for the caller only; not stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
}

/// The `202` answer of a command handled by a bot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandAccepted {
    pub invocation: Id,
    pub deadline: Micros,
}

/// What a bot receives for an invoked command (the ephemeral event
/// `command_invoked`, also the `data` of a subscription delivery).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandInvocation {
    pub invocation: Id,
    pub command: String,
    #[serde(default)]
    pub text: String,
    pub conversation: Id,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<Micros>,
    pub user: Id,
    /// The response handle (§9.9.2).
    pub response: String,
    pub deadline: Micros,
}

/// The message an interaction is about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InteractionMessage {
    pub ts: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<Micros>,
}

/// The control that was used.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InteractionAction {
    pub id: String,
    /// `button`, `select`, `multi_select`, `person_picker`,
    /// `conversation_picker`, `date_picker`, `time_picker`, `overflow`,
    /// `checkboxes` or `radio_buttons`.
    pub kind: String,
    #[serde(default)]
    pub value: String,
    /// The chosen values of a multiple-choice control (possibly empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
}

/// What a bot receives for a click (§9.9.4).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Interaction {
    pub interaction: Id,
    pub user: Id,
    pub conversation: Id,
    pub message: InteractionMessage,
    pub action: InteractionAction,
    pub response: String,
    pub deadline: Micros,
}

/// `POST /conversations/{c}/messages/{ts}/actions/{action_id}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClickAction {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// For `multi_select`, `checkboxes` and multiple pickers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
}

/// The `202` answer of a click.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClickAccepted {
    pub interaction: Id,
}

/// `POST /responses/{handle}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RespondBody {
    /// `ephemeral`, `in_channel` or `update`.
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    /// Modes `modal`, `modal_update` and `modal_push` (§9.12).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modal: Option<Value>,
    /// The view to update or push on (§9.12).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<Id>,
    /// The hash of the view as the bot last saw it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

/// `PUT /views/{view}` (§9.12).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateView {
    pub modal: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
}

/// `POST /views/{view}/push` (§9.12).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PushView {
    pub modal: Value,
}

/// The answer of opening, updating or pushing a view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewAck {
    pub view: Id,
    pub hash: String,
}

/// A subscription (§9.9.3); `secret` only on creation and rotation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Subscription {
    pub id: Id,
    pub bot: Id,
    pub url: String,
    #[serde(default)]
    pub events: Vec<String>,
    /// `active` or `disabled`.
    pub state: String,
    #[serde(default)]
    pub failures: u32,
    #[serde(default)]
    pub dropped: u64,
    #[serde(default)]
    pub created: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

/// `POST /subscriptions`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateSubscription {
    pub url: String,
    pub events: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<Id>,
}

/// `PATCH /subscriptions/{id}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchSubscription {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

/// The body of one subscription delivery (§9.9.3); `data` is the event as the
/// bot would receive it on a socket.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Delivery {
    pub id: Id,
    #[serde(rename = "type")]
    pub kind: String,
    pub workspace: Id,
    pub time: Micros,
    pub data: Value,
}

/// An automatic-reply rule (§9.9.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutoReply {
    pub id: Id,
    pub phrase: String,
    pub reply: String,
    #[serde(default)]
    pub created_by: Id,
    #[serde(default)]
    pub created: Micros,
}

/// `POST /auto-replies`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreateAutoReply {
    pub phrase: String,
    pub reply: String,
}

/// `PATCH /auto-replies/{id}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PatchAutoReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phrase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
}
