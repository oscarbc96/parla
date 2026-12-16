//! The crate's one integration test binary: one binary per crate instead of
//! one per file keeps link time down. Every `tests/*.rs` file must be listed
//! here as `mod <name>;` or its tests do not run (the exception: a file with
//! its own `[[test]]` entry in Cargo.toml).

mod activity;
mod app_commands;
mod boot;
mod canvas;
mod channel_admin;
mod client;
mod clips;
mod collections;
mod drafts;
mod files;
mod files_delete;
mod forward;
mod group_dms;
mod huddles;
mod interactive_blocks;
mod later;
mod limit;
mod lists;
mod me_command;
mod megaphone;
mod no_resend;
mod people;
mod pins_web;
mod reads;
mod record;
mod saved_web;
mod scheduled;
mod search;
mod secret;
mod sections;
mod signin;
mod team;
mod threads;
mod usergroups;
mod validate;
mod writes;
