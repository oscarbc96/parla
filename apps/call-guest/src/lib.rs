//! The call guest join page (server spec 8.6.7, protocol 9.5.2).
//!
//! The logic is plain Rust and tested on the host: [`model`] is the guest
//! flow as a state machine, [`support`] decides whether the browser can hold
//! a call, [`strings`] holds every sentence. The browser part (`web`, only
//! on wasm32) reads the DOM, talks to this server and drives the upstream
//! library `videocall-client`, patched so that its own RSA and AES scheme is
//! gone and a frame encryption hook takes its place; [`e2ee`] implements that
//! hook on `call_crypto`, and [`group`] is the guest's MLS session over the
//! guest socket that feeds it keys (on when the call is encrypted).
//! [`webinar`] holds a webinar's frames and state: an attendee guest only
//! watches, raises a hand, reacts and asks, until brought on stage.

pub mod e2ee;
pub mod group;
pub mod model;
pub mod strings;
pub mod support;
pub mod webinar;

#[cfg(target_arch = "wasm32")]
mod web;
