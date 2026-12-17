//! The crate's one integration test binary: one binary per crate instead of
//! one per file keeps link time down. Every `tests/*.rs` file must be listed
//! here as `mod <name>;` or its tests do not run (the exception: a file with
//! its own `[[test]]` entry in Cargo.toml).

mod support {
    pub mod fake_server;
}

mod app_commands;
mod channel_events;
mod conn;
mod drafts;
mod event;
mod group_dms;
mod huddle;
mod pins;
mod record;
mod sections;
mod stars;
mod usergroups;
