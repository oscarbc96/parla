//! Message actions: an entry of the message menu the user picked, delivered
//! through the guest's `message-actions` export.

use std::time::Duration;

use crate::engine::{PluginEngine, PluginInstance};
use crate::guest::{self, GuestError};
use crate::linker::Handling;
use crate::view::{self, InvokeContext, MessageRef};

/// Deadline of one `message-action` call.
pub const MESSAGE_ACTION_DEADLINE: Duration = Duration::from_secs(10);

const INTERFACE: (&str, &str) = (
    "parla:client-plugin/message-actions@0.2.0",
    "message-actions",
);

/// Why a `message-action` call failed.
pub type MessageActionError = GuestError;

/// `message-actions.message-action`: the user picked the action `id` on
/// `message`. A user action: `ui.copy` and `ui.open-url` are allowed while
/// the guest handles it. Deadline: [`MESSAGE_ACTION_DEADLINE`].
pub async fn message_action(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    id: &str,
    message: &MessageRef,
    context: &InvokeContext,
) -> Result<(), MessageActionError> {
    let params = (
        id.to_owned(),
        view::message_ref_to_wit(message),
        view::context_to_wit(context),
    );
    guest::call(
        engine,
        instance,
        INTERFACE,
        "message-action",
        params,
        MESSAGE_ACTION_DEADLINE,
        Handling::UserAction,
    )
    .await
}
