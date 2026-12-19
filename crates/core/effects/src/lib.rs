//! The provider round trips of a workspace session, shared by every host.
//!
//! A host (the desktop app, the browser app) runs the [`Effect`]s the reducer
//! emits. Most of them are plain round trips: ask the provider, feed one
//! [`Input`] back. They live here as plain async functions with no spawn, no
//! timer and no clock, so each host keeps its own executor, bookkeeping and
//! notifications and only the calls are shared.
//!
//! [`Runner::start`] runs any round-trip effect and says how it [`Settled`];
//! the per-arm functions ([`call`], [`send`], [`around`], ...) are what a host
//! with its own bookkeeping around one arm calls directly.

pub mod cache;
mod calls;
pub mod catch_up;
mod messages;
mod runner;
mod window;
mod writer;

pub use calls::{call, load};
pub use messages::{
    app_commands, between, custom_emoji, delete, delete_file, edit, history, mark_thread_read,
    react, replies, reply, run_app_command, send, user_group_members, user_groups,
};
pub use runner::{Runner, Settled};
pub use window::{Older, around, newer, newer_stuck, older};
pub use writer::{Write, Writer};
