//! App commands: slash commands an installed app answers (`/poll`, `/standup`).

use std::sync::Arc;

use crate::model::ProviderError;
use crate::reduce::{Changed, Effect};
use crate::state::WorkspaceState;

/// One command an app of the workspace answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppCommand {
    /// What follows the slash, lowercase (`poll`).
    pub name: String,
    pub description: String,
    /// An argument hint (`[question] "a" "b"`); empty when there is none.
    pub usage: String,
    /// The app's display name.
    pub app: String,
    /// The provider's own id for the app, given back to run the command.
    pub key: String,
}

/// Why running an app command failed.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum AppCommandError {
    /// The app did not answer in time.
    #[error("the app did not answer")]
    NoAnswer,
    /// The command cannot be used in a thread.
    #[error("not available in threads")]
    NotInThreads,
    /// The workspace has no such command (anymore).
    #[error("unknown command")]
    Unknown,
    #[error(transparent)]
    Provider(ProviderError),
}

/// Most commands kept per workspace.
pub const MAX_APP_COMMANDS: usize = 2000;

/// The provider's answer: replaces the list.
pub(crate) fn loaded(state: &mut WorkspaceState, mut all: Vec<AppCommand>, fx: &mut Vec<Effect>) {
    if all.len() > MAX_APP_COMMANDS {
        all.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.key.cmp(&b.key)));
        all.truncate(MAX_APP_COMMANDS);
    }
    state.app_commands = Arc::from(all);
    fx.push(Effect::Changed(Changed::AppCommands));
}
