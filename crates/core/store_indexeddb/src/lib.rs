//! The browser's [`store::Store`]: rows in IndexedDB, one database per account.
//!
//! Provider-neutral. The real implementation exists on `wasm32-unknown-unknown`
//! only; on a host the crate is empty, so workspace commands keep working. The
//! schema, the transaction rule and the limits are in `docs/store-indexeddb.md`.
//!
//! The transaction rule: one transaction per store operation. Every request of
//! the operation is issued from the code that opens the transaction, or from
//! the callback or continuation of an earlier request of the same transaction;
//! nothing else is awaited while a transaction is open, so it never goes idle
//! and auto-commits half way.

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod idb;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod js;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod messages;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod rows;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub mod schema;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod search;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod store_impl;

#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    feature = "test-support"
))]
#[doc(hidden)]
pub use idb::map_open_js as map_open_js_error;
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub use idb::{BLOCKED, UNAVAILABLE, is_blocked, is_unavailable, map_js_error};
/// The transaction and request plumbing, for the tests of its rules. Only with
/// the `test-support` feature: it is not part of the store's API.
#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    feature = "test-support"
))]
#[doc(hidden)]
pub use idb::{Tx, begin, live_request_handlers, request, running_transactions};
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub use store_impl::{IdbStore, LIST_MAX, SEARCH_SCAN_MAX};
