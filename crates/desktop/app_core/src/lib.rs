//! The leaf pieces of the desktop app that its plugin host and settings window
//! share: logging, the background runtime, the action definitions, the shortcut
//! model, the title bar and window options, and the link handler types. Nothing
//! here depends on the workspace or session types of the `parla` crate, which
//! re-exports each module at its old path.

pub mod actions;
pub mod link_handler;
pub mod log;
pub mod runtime;
pub mod shortcuts;
pub mod titlebar;
pub mod window_options;
