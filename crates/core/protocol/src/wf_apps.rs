//! Steps supplied by apps, buttons on workflow messages and the interaction a
//! run sends to the app of its step (§9.11a).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Id, Micros};

/// Inputs, and outputs, one app step declares.
pub const MAX_STEP_FIELDS: usize = 20;
/// Steps one bot supplies in a workspace.
pub const MAX_BOT_STEPS: usize = 50;
/// How long a run waits for an app to answer its step: 15 minutes.
pub const STEP_TIMEOUT_US: u64 = 15 * 60 * 1_000_000;
/// How long a run waits for a button to be clicked: 7 days.
pub const BUTTON_TIMEOUT_US: u64 = 7 * 24 * 3_600 * 1_000_000;
/// Buttons on one `send_message` step.
pub const MAX_BUTTONS: usize = 5;
/// The types of an input or output: `text`, `user`, `channel`, `number`,
/// `boolean`.
pub const STEP_FIELD_TYPES: [&str; 5] = ["text", "user", "channel", "number", "boolean"];

/// One input or output of an app step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppStepField {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
    /// Only for inputs: the step may not run without it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// `POST /workflow-steps`: a bot registers (or replaces) a step it supplies.
/// A person who manages the bot names it in `bot`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterAppStep {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub inputs: Vec<AppStepField>,
    #[serde(default)]
    pub outputs: Vec<AppStepField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<Id>,
}

/// A registered step (`GET /workflow-steps`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppStep {
    pub bot: Id,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub inputs: Vec<AppStepField>,
    #[serde(default)]
    pub outputs: Vec<AppStepField>,
    #[serde(default)]
    pub created: Micros,
}

/// The body of `POST /workflow-runs/{run}/steps/{i}/complete` (`outputs`) and
/// of `.../fail` (`error`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StepAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The `data` of the `interaction` an app receives when a run reaches its
/// step (`kind` is `step_executed`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepExecuted {
    pub kind: String,
    pub run: Id,
    /// The index to answer on.
    pub step: u32,
    pub name: String,
    pub inputs: Map<String, Value>,
    pub workflow: Id,
    pub user: Id,
    pub deadline: Micros,
}

/// A button of a `send_message` step: a click by a member who can see the
/// message continues the run, and the first click wins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowButton {
    pub id: String,
    pub label: String,
}
