//! Parla's WebAssembly plugin host. Plugins are `wasm32` components built
//! against `parla_client_plugin_api`. The host loads them with wasmtime, gives each
//! a capability set from its manifest, and enforces epoch and memory limits.

mod api;
pub mod backend;
pub mod cache;
pub mod caps;
mod clock;
pub mod composer_checks;
pub mod context;
pub mod engine;
pub mod epoch;
pub mod exec;
pub mod guest;
pub mod i18n;
pub mod install;
pub mod lifecycle;
pub mod limits;
pub mod linker;
pub mod manifest;
pub mod media;
pub mod message_actions;
pub mod package;
pub mod registry;
pub mod renderer;
pub mod slash;
pub mod view;
pub mod views;

pub use context::PluginContext;

/// The component model types [`engine::PluginEngine::call`] exchanges, so the
/// app can call a plugin export without a direct `wasmtime` dependency.
pub use wasmtime;
