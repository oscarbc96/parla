//! A provider-neutral native child web view (wry) attached to a host window.
//!
//! The pure parts (logical bounds, host allowlist) build everywhere; the
//! web view itself is macOS only, like the sign-in browser window. The view
//! is not `Send`: create, use and drop it on the main thread. It exists only
//! while its owner holds it (no preload, no timers).
//!
//! [`preview`] is a separate, locked-down view for untrusted HTML files.

mod allow;
mod bounds;
#[cfg(target_os = "macos")]
mod child;
pub mod preview;

pub use allow::{host_allowed, https_host_allowed};
pub use bounds::Bounds;
#[cfg(target_os = "macos")]
pub use child::{
    ChildWebView, ChildWebViewBuilder, PageLoad, fetch_data_store_identifiers, open_external,
    remove_data_store,
};
