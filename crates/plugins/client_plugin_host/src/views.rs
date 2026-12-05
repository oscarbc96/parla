//! View events: what the user did in one of the plugin's views (a panel, a
//! rendered link), delivered through the guest's `views` export.

use std::time::Duration;

use client_plugin_view::ViewEvent;

use crate::engine::{PluginEngine, PluginInstance};
use crate::guest::{self, GuestError};
use crate::linker::Handling;
use crate::view;

/// Deadline of one `view-event` call; the plugin may run a local program.
/// The time the user takes to answer a write confirmation is not counted
/// (see [`HostBackend::exec_confirm`](crate::backend::HostBackend::exec_confirm)).
pub const VIEW_EVENT_DEADLINE: Duration = Duration::from_secs(5);

const INTERFACE: (&str, &str) = ("parla:client-plugin/views@0.1.0", "views");

/// Why a `view-event` call failed.
pub type ViewEventError = GuestError;

/// `views.view-event` for `view_id`, a view the host gave this instance
/// (it owns the view from now on, until [`ViewEvent::Closed`]). Every event
/// but [`ViewEvent::Refresh`] is a user action: `ui.copy` and `ui.open-url`
/// are allowed while the guest handles it. Deadline:
/// [`VIEW_EVENT_DEADLINE`].
pub async fn view_event(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    view_id: &str,
    event: &ViewEvent,
) -> Result<(), ViewEventError> {
    view_event_within(engine, instance, view_id, event, VIEW_EVENT_DEADLINE).await
}

/// [`view_event`] with another deadline (tests use a short one).
#[doc(hidden)]
pub async fn view_event_within(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    view_id: &str,
    event: &ViewEvent,
    deadline: Duration,
) -> Result<(), ViewEventError> {
    instance.own_view(view_id);
    let handling = match event {
        ViewEvent::Refresh => Handling::Refresh,
        _ => Handling::UserAction,
    };
    let params = (view_id.to_owned(), view::event_to_wit(event));
    let result = guest::call(
        engine,
        instance,
        INTERFACE,
        "view-event",
        params,
        deadline,
        handling,
    )
    .await;
    if matches!(event, ViewEvent::Closed) {
        instance.forget_view(view_id);
    }
    result
}
