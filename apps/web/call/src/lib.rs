//! The call module of the browser app: the guest "join call" page (server spec 8.6.7, protocol
//! 9.5.2) and, later, calls for signed-in members.
//!
//! The IO-free logic (the guest flow state machine, the support check, the strings, the frame
//! encryption hook and the guest's MLS session, the webinar state) lives in
//! `native_call_guest`, shared with the app, and is re-exported here under its module names. The
//! browser part (`web`, only on wasm32) reads the DOM, talks to the server and drives the
//! upstream library `videocall-client`, patched so that its own RSA and AES scheme is gone and a
//! frame encryption hook takes its place. It is a separate wasm file, never linked into the GPUI
//! app's module.

pub use native_call_guest::{e2ee, group, model, strings, support, webinar};

#[cfg(target_arch = "wasm32")]
mod web;
