//! The official GIF provider plugins, wired to the app: their catalog, the
//! package download and the manager that installs and runs them.
//!
//! The app ships no plugin code. Only `parla` wires `client_plugin_host` to the app;
//! the core crates stay provider-neutral and the picker only sees
//! [`components::gif_picker`]. What needs the app's own types (the settings
//! window, the write-confirm window, the workspace session) comes in through
//! [`HostHooks`] and [`InstallHost`].

// The texts this crate shows (the consent rows, the permission toast, the
// turned-off notice) are messages of the app's own catalog, `parla`: this `t!`
// looks them up there. The ids live in `apps/desktop/i18n`; `i18n:check`
// finds this macro (it forwards to `"parla"`), counts its ids as uses and
// fails on an id the app catalog lacks.
macro_rules! t {
    ($cx:expr, $id:literal $(, $k:ident = $v:expr)* $(,)?) => {{
        match i18n::__private::args([
            $((stringify!($k), i18n::__private::ArgValue::into_value($v)),)*
        ]) {
            args => {
                use i18n::Translate as _;
                ($cx).localizer().format("parla", $id, Some(&args))
            }
        }
    }};
}

pub mod backend;
pub mod browser;
pub mod consent;
pub mod denied;
pub mod download;
pub mod exec;
pub mod index;
pub mod manager;
pub mod official;
pub mod pin_notice;
pub mod plugin_image;
pub mod previews;
pub mod safe_mode;
pub mod secrets;
pub mod ui;
pub mod web;

pub use client_plugin_host::lifecycle::FailureReason;

pub use manager::{
    GifSourceHandle, InstallFailure, InstallHost, ManagerConfig, PinDropped, PluginBlock,
    PluginManager, PluginStop, ProviderInfo, ProviderState,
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

/// What the app lends the plugin runtime, as plain function pointers so
/// nothing is boxed or allocated on a hot path. Installed by [`install`] (and
/// by the app before it installs [`ui`] alone); when absent the actions do
/// nothing.
#[derive(Clone, Copy)]
pub struct HostHooks {
    /// Opens Settings on the Plugins page (the permission toast's **Review**).
    pub open_plugin_settings: fn(&mut gpui::App),
    /// Declines the pending write prompts of a plugin instance that is gone.
    pub decline_plugin: fn(&str, &mut gpui::App),
    /// The set of installed plugins changed (an install or an uninstall
    /// finished); the app refreshes what it derives from it.
    pub plugins_changed: fn(&mut gpui::App),
}

impl gpui::Global for HostHooks {}

/// Tells the app an install or an uninstall of a plugin finished, so what it
/// derives from the installed set (the composer's slash commands) follows.
/// Nothing without the hooks.
pub fn plugins_changed(cx: &mut gpui::App) {
    if let Some(host) = cx.try_global::<HostHooks>().copied() {
        (host.plugins_changed)(cx);
    }
}
