//! Parla chat server core: the command line over the HTTP and socket layer.
//!
//! The router, state, auth, services, archive, workflows and ops live in
//! `server_http`; they are re-exported here at their old paths. This crate
//! keeps the command line (`cli`) and the channel JSON import (`channel_json`),
//! so an edit to either does not rebuild the handlers, and the other way round.

// `ApiError` holds a protocol error body whose size depends on the `serde_json`
// features the dependency graph unifies; boxing it everywhere buys nothing.
#![allow(clippy::result_large_err)]

pub mod channel_json;
pub mod cli;

pub use server_http::{
    AppState, Config, Part, Parts, Server, ServerBuilder, app, serve, serve_with_shutdown,
};
pub use server_http::{
    archive, auth, automation, blob, config, crypt, e2ee, extract, features, guest_page, guests,
    http, inbound_mail, lang, list_import, media, ops, orgs, previews, push, ratelimit, realtime,
    seams, services, state, store, web_client, webinars, workflows,
};
