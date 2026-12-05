//! The official GIF provider plugins, wired to the app: their catalog, the
//! package download and the manager that installs and runs them.
//!
//! The app ships no plugin code. Only `parla` wires `client_plugin_host` to the app;
//! the core crates stay provider-neutral and the picker only sees
//! [`components::gif_picker`].

pub mod backend;
pub mod browser;
pub mod consent;
pub mod denied;
pub mod download;
pub mod exec;
pub mod index;
pub mod manager;
pub mod official;
pub mod previews;
pub mod safe_mode;
pub mod secrets;
pub mod ui;

pub use client_plugin_host::lifecycle::FailureReason;

pub use manager::{
    GifSourceHandle, InstallFailure, ManagerConfig, PluginManager, PluginStop, ProviderInfo,
    ProviderState,
};

/// Installs the GIF providers at startup. Does no work until the first picker
/// or Settings call; the catalog is the only thing this build knows.
pub use manager::install;

/// The plugin secrets store, for "Delete all data", which removes every
/// plugin's secrets through each plugin's key index. Set by [`install`];
/// tests set one on `secrets::MemorySecrets`.
#[derive(Clone)]
pub struct PluginSecretsHandle(pub std::sync::Arc<dyn secrets::Secrets>);

impl gpui::Global for PluginSecretsHandle {}
