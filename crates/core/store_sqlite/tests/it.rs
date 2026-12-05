//! The crate's one integration test binary: one binary per crate instead of
//! one per file keeps link time down. Every `tests/*.rs` file must be listed
//! here as `mod <name>;` or its tests do not run (the exception: a file with
//! its own `[[test]]` entry in Cargo.toml).

mod app_db;
mod app_plugins;
mod contract;
mod delete_conversation;
mod enqueue_order;
mod file_deleted;
mod files_query;
mod free_space;
mod latest_query;
mod macos_link;
mod open;
mod open_flag_fts;
mod participants;
mod remove;
mod retention;
mod rows;
mod search;
mod search_plan;
mod topic;
mod vectors_plan;
