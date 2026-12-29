//! Parla in the browser: the app shell the server serves at `/app/` (web client
//! design 4.1). The logic that does not touch the browser lives here, so
//! `cargo test` covers it on the host: the router on the URL fragment, the boot
//! configuration, server address entry, the OAuth callback and the root view.
//! `boot` (wasm only) wires it to the page.

i18n::namespace!("web");

pub mod a11y_pref;
mod address;
pub mod attach;
mod call;
pub mod call_bridge;
mod callback;
mod config;
#[cfg(feature = "demo")]
pub mod demo;
pub mod device_store;
pub mod dom;
pub mod download;
pub mod loader_colors;
pub mod notify;
mod root;
mod route;
mod session;
mod settings_panel;
pub mod settings_state;
mod shell;
mod sign_in;
pub mod update;
pub mod web_settings;

#[cfg(target_arch = "wasm32")]
mod boot;
#[cfg(target_arch = "wasm32")]
mod call_module;

pub use address::{AddressError, normalise_server_address};
pub use call::{
    CallId, CallPort, CallReport, CallReporter, CallState, GuestLink, SharedPort, StageRect,
    VideoTile,
};
pub use callback::Callback;
pub use config::{BootConfig, BootError, Mode};
pub use root::{Resume, RootEvent, Started, Starter, WebRoot};
pub use route::Route;
pub use session::{SEARCH_KEPT, SessionEvent, THREAD_DRAFTS_MAX, WebSession};
pub use settings_panel::{SettingsPanel, SettingsPanelEvent};
pub use shell::{FileViewer, MAIN_LANDMARK, SIDEBAR_LANDMARK, Shell, ShellEvent};

/// The `web` message catalog, for `i18n::gpui::add_catalog`.
pub fn catalog() -> &'static i18n::Catalog {
    &CATALOG
}
