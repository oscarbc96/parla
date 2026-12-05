//! Calls into a guest's optional exports (`renderer`, `views`,
//! `message-actions`): the shared error type and the one call path, which
//! says what the instance is handling while the guest runs.

use std::time::Duration;

use wasmtime::component::{ComponentType, Lift, Lower};

use crate::api::parla::client_plugin::types as wit_types;
use crate::engine::{CallError, PluginEngine, PluginInstance};
use crate::linker::Handling;

/// Why a call into a plugin failed: the guest's own `error`, or what the
/// host saw (the deadline, a crash, a missing export).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GuestError {
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("denied: {0}")]
    Denied(String),
    #[error("unsupported")]
    Unsupported,
    #[error("not found")]
    NotFound,
    #[error("limit: {0}")]
    Limit(String),
    #[error("offline")]
    Offline,
    #[error("cancelled")]
    Cancelled,
    #[error("failed: {0}")]
    Failed(String),
    #[error("the plugin ran past its deadline")]
    Deadline,
    #[error("the plugin crashed")]
    Crashed,
    #[error("the plugin does not export {0}")]
    NotExported(&'static str),
}

impl From<CallError> for GuestError {
    fn from(e: CallError) -> Self {
        match e {
            CallError::Deadline => Self::Deadline,
            // The export has another signature, or the engine failed.
            CallError::Host(why) => Self::Failed(why),
            _ => Self::Crashed,
        }
    }
}

impl From<wit_types::Error> for GuestError {
    fn from(e: wit_types::Error) -> Self {
        use wit_types::Error as E;
        match e {
            E::Denied(why) => Self::Denied(why),
            E::Unsupported => Self::Unsupported,
            E::NotFound => Self::NotFound,
            E::Limit(what) => Self::Limit(what),
            E::Invalid(why) => Self::Invalid(why),
            E::Offline => Self::Offline,
            E::Cancelled => Self::Cancelled,
            E::Failed(why) => Self::Failed(why),
        }
    }
}

/// Calls `interface`'s function `name`, which returns `result<T, error>`,
/// with `deadline`. `handling` is what the instance's host calls see while
/// the guest runs; it is back to [`Handling::Background`] afterwards.
pub(crate) async fn call<P, T>(
    engine: &PluginEngine,
    instance: &mut PluginInstance,
    (interface, short): (&str, &'static str),
    name: &str,
    params: P,
    deadline: Duration,
    handling: Handling,
) -> Result<T, GuestError>
where
    P: wasmtime::component::ComponentNamedList + Lower + Send + Sync,
    T: ComponentType + Lift + Send + Sync + 'static,
{
    let func = instance
        .export_func(interface, name)
        .ok_or(GuestError::NotExported(short))?;
    instance.store_mut().data_mut().set_handling(handling);
    let result = engine
        .call_typed::<P, (Result<T, wit_types::Error>,)>(instance, func, params, deadline)
        .await;
    instance
        .store_mut()
        .data_mut()
        .set_handling(Handling::Background);
    let (result,) = result?;
    result.map_err(Into::into)
}
