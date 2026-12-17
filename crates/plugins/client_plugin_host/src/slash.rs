//! Slash commands: a `[[slash]]` entry the user ran from the composer,
//! delivered through the guest's `slash-commands` export. The plugin sees
//! (and may change) the composer draft through the `composer` host
//! functions while the call runs.

use std::time::Duration;

use client_plugin_view::ViewTree;
use wasmtime::component::{ComponentType, Lift};

use crate::api::parla::client_plugin::view as wit;
use crate::engine::{PluginEngine, PluginInstance};
use crate::guest::{self, GuestError};
use crate::linker::Handling;
use crate::manifest::{Manifest, Slash};
use crate::view::{self, InvokeContext};

/// Deadline of one `run-slash` call.
pub const SLASH_DEADLINE: Duration = Duration::from_secs(10);

/// Most bytes of `args` a slash command takes.
pub const MAX_ARGS_BYTES: usize = 4 * 1024;

/// Most bytes of a composer draft the plugin handles (the WIT's 40 KB).
pub const MAX_DRAFT_BYTES: usize = 40 * 1024;

const INTERFACE: (&str, &str) = ("parla:client-plugin/slash-commands@0.2.0", "slash-commands");

/// Why a `run-slash` call failed.
pub type SlashError = GuestError;

/// The composer draft a slash command works on: the composer text below the
/// `/name args` line, and the cursor in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposerDraft {
    pub text: String,
    /// Byte offset into `text`.
    pub cursor: usize,
}

/// What a slash command asks the app to do.
#[derive(Clone, Debug, PartialEq)]
pub enum SlashOutcome {
    /// Nothing more; the draft is whatever the plugin left in it.
    None,
    /// Replace the draft with this text.
    ReplaceDraft(String),
    /// Show this validated tree in a note only the user sees.
    Ephemeral(ViewTree),
    /// Open the plugin's view with this id (a panel it opened).
    Open(String),
}

/// The WIT `slash-result` variant.
#[derive(ComponentType, Lift)]
#[component(variant)]
enum WitSlashResult {
    #[component(name = "none")]
    None,
    #[component(name = "replace-draft")]
    ReplaceDraft(String),
    #[component(name = "ephemeral")]
    Ephemeral(wit::ViewTree),
    #[component(name = "open")]
    Open(String),
}

/// The slash command `name` (without its leading `/`) of `manifest`, found
/// without regard to case.
pub fn slash_for<'a>(manifest: &'a Manifest, name: &str) -> Option<&'a Slash> {
    manifest.contributions.slash.iter().find(|s| {
        s.name
            .strip_prefix('/')
            .unwrap_or(&s.name)
            .eq_ignore_ascii_case(name)
    })
}

/// `slash-commands.run-slash` for the command `name` (with its leading `/`,
/// as the manifest has it) and the rest of its line `args`, under the
/// host-assigned `view_id`, which the instance owns from now on. While the
/// guest runs, the `composer` functions work on `draft`. A user action:
/// `ui.copy` and `ui.open-url` are allowed. Returns the outcome and the
/// final draft: the text of a `replace-draft` result, else what the plugin
/// left in the composer context. Deadline: [`SLASH_DEADLINE`].
pub async fn run_slash(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    view_id: &str,
    name: &str,
    args: &str,
    context: &InvokeContext,
    draft: ComposerDraft,
) -> Result<(SlashOutcome, String), SlashError> {
    if args.len() > MAX_ARGS_BYTES {
        return Err(GuestError::Limit("the arguments are over 4 KB".to_owned()));
    }
    if draft.text.len() > MAX_DRAFT_BYTES {
        return Err(GuestError::Limit("the draft is over 40 KB".to_owned()));
    }
    instance.own_view(view_id);
    instance.store_mut().data_mut().set_composer(Some(draft));
    let params = (
        view_id.to_owned(),
        name.to_owned(),
        args.to_owned(),
        view::context_to_wit(context),
    );
    let result: Result<WitSlashResult, GuestError> = guest::call(
        engine,
        instance,
        INTERFACE,
        "run-slash",
        params,
        SLASH_DEADLINE,
        Handling::UserAction,
    )
    .await;
    // Always cleared, also when the call failed.
    let left = instance.store_mut().data_mut().take_composer();
    let left = left.map(|d| d.text).unwrap_or_default();
    let outcome = match result? {
        WitSlashResult::None => SlashOutcome::None,
        WitSlashResult::ReplaceDraft(text) => {
            if text.len() > MAX_DRAFT_BYTES {
                return Err(GuestError::Limit("the draft is over 40 KB".to_owned()));
            }
            return Ok((SlashOutcome::ReplaceDraft(text.clone()), text));
        }
        WitSlashResult::Ephemeral(tree) => {
            let tree = view::checked_tree(tree, instance.grant()).map_err(|e| match e {
                client_plugin_view::ViewError::Invalid(why) => GuestError::Invalid(why),
                client_plugin_view::ViewError::Limit(why) => GuestError::Limit(why),
            })?;
            SlashOutcome::Ephemeral(tree)
        }
        WitSlashResult::Open(view) => SlashOutcome::Open(view),
    };
    Ok((outcome, left))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{ManifestSource, parse};

    fn manifest() -> Manifest {
        parse(
            r#"id = "slash-test"
name = "Slash"
version = "0.1.0"
api = "0.2"

[[slash]]
name = "/shrug"
description = "Shrug"

[[slash]]
name = "/todo"
description = "Todo"
usage = "/todo <text>"
"#,
            ManifestSource::Package,
        )
        .expect("valid manifest")
    }

    #[test]
    fn a_command_is_found_by_name_without_regard_to_case() {
        let m = manifest();
        assert_eq!(slash_for(&m, "shrug").unwrap().name, "/shrug");
        assert_eq!(slash_for(&m, "TODO").unwrap().name, "/todo");
        assert!(slash_for(&m, "nope").is_none());
        assert!(slash_for(&m, "/shrug").is_none());
    }
}
