//! The call guest join page (server spec 8.6.7, protocol 9.5.2).
//!
//! The IO-free logic (the guest flow state machine, the support check, the strings, the frame
//! encryption hook and the guest's MLS session, the webinar state) lives in
//! `native_call_guest`, shared so the browser app can use it, and is re-exported here under its old
//! module names. The browser part (`web`, only on wasm32) reads the DOM, talks to this server
//! and drives the upstream library `videocall-client`, patched so that its own RSA and AES
//! scheme is gone and a frame encryption hook takes its place.

pub use native_call_guest::{e2ee, group, model, strings, support, webinar};

#[cfg(target_arch = "wasm32")]
mod web;
