//! Parla application shell: globals, reload wiring, actions and the root view.

// The catalog is embedded from `i18n/*.ftl`; `t!` is defined here for every module.
i18n::namespace!("parla");

pub mod about;
pub use app_core::actions;
pub use app_core::ai_backend;
pub use app_core::app_confirm;
pub mod app_icon;
mod app_state;
pub mod ask;
pub mod call_dock;
pub mod call_invite;
pub mod call_manager;
pub mod call_mini_window;
pub mod call_video;
pub mod call_window;
pub mod canvas_viewer;
pub mod catch_up;
pub mod catch_up_all;
pub mod clip_recorder;
pub mod code_viewer;
pub mod crash;
pub mod crash_dialog;
mod custom_emoji;
pub mod delete_confirm;
#[cfg(feature = "fixture")]
pub mod demo;
pub mod forward;
pub mod region_border;
pub use app_core::dev_credentials;
pub use settings_window::device_check;
pub mod diagnostics;
pub mod drafts;
mod drafts_sync;
pub mod error_text;
pub mod expiring_banner;
pub mod expiry_banner;
pub mod files;
pub mod fonts;
pub mod html_preview;
pub mod idle_lock;
pub mod instance;
mod last_open;
#[cfg(target_os = "macos")]
mod legacy_keychain;
pub mod link_handler;
pub mod links;
pub mod list_viewer;
pub mod live_calls;
pub mod local_schedules;
pub use app_core::log;
pub mod login_item;
pub mod main_window;
pub mod mcp_backend;
pub mod mcp_host;
pub mod mcp_status;
pub mod media;
pub mod media_viewer;
pub mod menus;
mod multi_sign_in;
pub mod nav_history;
pub mod notifications;
pub mod notify_controls;
pub mod offline_banner;
#[cfg(feature = "fixture")]
pub mod perf;
pub mod platform;
pub mod plugin_window;
pub mod plugins;
pub mod popout;
pub use app_core::process_stats;
mod provider_calls;
pub mod providers;
pub mod quarantine;
pub mod reminders;
pub mod removal;
pub mod ringer;
pub mod root_view;
pub use app_core::runtime;
pub use app_core::secret_store;
pub mod semantic_index;
pub mod send_ledger;
pub mod send_timing;
pub mod session;
pub mod settings_window;
pub use app_core::shortcuts;
pub mod sidebar_sections;
pub mod sign_in_window;
pub mod split;
pub mod store_banner;
pub mod video_codecs;
pub use app_core::store_keys;
pub mod store_usage;
pub use app_core::titlebar;
pub mod toast;
pub mod tour_state;
pub mod tray;
pub mod update_banner;
pub mod update_toast;
pub mod updates;
pub use app_core::window_options;
pub mod window_state;
pub mod workspaces;
pub mod write_confirm_window;

/// The app shell catalog, for `i18n::gpui::init`.
pub fn catalog() -> &'static i18n::Catalog {
    &CATALOG
}

pub use app_state::{
    active_theme, follow_system_appearance, handle_change, increase_contrast_changed, init,
    init_without_watcher, system_appearance_changed,
};
pub use components::{Toast, ToastKind, Toasts};
pub use toast::ConfigBanner;
