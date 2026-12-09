//! The leaf pieces of the desktop app that its plugin host and settings window
//! share: logging, the secret and development-credential stores, the store
//! key source, the background runtime, the action definitions, the shortcut
//! model, the title bar and window options, and the link handler types. Nothing
//! here depends on the workspace or session types of the `parla` crate, which
//! re-exports each module at its old path.

pub mod actions;
pub mod ai_backend;
pub mod app_confirm;
pub mod dev_credentials;
pub mod link_handler;
pub mod log;
pub mod process_stats;
pub mod release;
pub mod runtime;
pub mod secret_store;
pub mod shortcuts;
pub mod store_keys;
pub mod titlebar;
pub mod window_options;
