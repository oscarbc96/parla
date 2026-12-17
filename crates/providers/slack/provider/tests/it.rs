//! The crate's one integration test binary: one binary per crate instead of
//! one per file keeps link time down. Every `tests/*.rs` file must be listed
//! here as `mod <name>;` or its tests do not run (the exception: a file with
//! its own `[[test]]` entry in Cargo.toml).

mod activity;
mod call_attendee;
mod call_gestures;
mod call_surface;
mod catalog;
mod channel_admin;
mod codec;
mod collections;
mod drafts;
mod factory_m3;
mod files;
mod huddles;
mod interactive;
mod lists;
mod members;
mod native_call_join;
mod notify_text;
mod people;
mod permalink;
mod presence_dm;
mod provider;
mod reminders;
mod search;
mod sections;
mod shared;
mod sign_in;
mod sign_in_nav;
mod user_groups;
